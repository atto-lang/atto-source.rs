#include "atto_actor_journal_v1_proof.h"
#include <assert.h>
#include <stdio.h>
static void sql(sqlite3 *db,const char *q){assert(sqlite3_exec(db,q,NULL,NULL,NULL)==SQLITE_OK);}
static void row(sqlite3 *db,const char *table,const char *column,int index,const char *p){
    char q[256];unsigned char hash[32];size_t n=strlen(p);sqlite3_stmt *s=NULL;
    assert(SHA256((const unsigned char*)p,n,hash));
    snprintf(q,sizeof(q),"INSERT INTO %s(actor_id,state_slot,%s,payload,payload_sha256%s) VALUES('a','main',?1,?2,?3%s)",table,column,!strcmp(column,"item_index")?",operation_id":"",!strcmp(column,"item_index")?",'op'":"");
    assert(sqlite3_prepare_v2(db,q,-1,&s,NULL)==SQLITE_OK);assert(sqlite3_bind_int(s,1,index)==SQLITE_OK);assert(sqlite3_bind_blob(s,2,p,(int)n,SQLITE_TRANSIENT)==SQLITE_OK);assert(sqlite3_bind_blob(s,3,hash,32,SQLITE_TRANSIENT)==SQLITE_OK);assert(sqlite3_step(s)==SQLITE_DONE);sqlite3_finalize(s);
}
int main(void){
    sqlite3 *db=NULL;assert(sqlite3_open(":memory:",&db)==SQLITE_OK);
    sql(db,ATTO_PROOF_SCHEMA "CREATE TABLE atto_event_stream_events(actor_id TEXT,state_slot TEXT,version INTEGER,payload BLOB,payload_sha256 BLOB);CREATE TABLE atto_event_stream_outbox(actor_id TEXT,state_slot TEXT,item_index INTEGER,payload BLOB,payload_sha256 BLOB,operation_id TEXT);");
    atto_event_blob events[]={{"one",3},{"two",3}},outbox[]={{"notify",6}};
    atto_event_command c={.actor_id="a",.state_slot="main",.operation_id="op",.events=events,.event_count=2,.outbox=outbox,.outbox_count=1};
    assert(atto_verify_batch_proof(db,"a","main","op",0,2,NULL)==ATTO_EVENT_CORRUPT);
    sql(db,"BEGIN");row(db,"atto_event_stream_events","version",1,"one");row(db,"atto_event_stream_events","version",2,"two");row(db,"atto_event_stream_outbox","item_index",0,"notify");assert(atto_write_batch_proof(db,&c)==ATTO_EVENT_OK);sql(db,"ROLLBACK");
    assert(atto_verify_batch_proof(db,"a","main","op",0,2,NULL)==ATTO_EVENT_CORRUPT);
    sql(db,"BEGIN");row(db,"atto_event_stream_events","version",1,"one");row(db,"atto_event_stream_events","version",2,"two");row(db,"atto_event_stream_outbox","item_index",0,"notify");assert(atto_write_batch_proof(db,&c)==ATTO_EVENT_OK);sql(db,"COMMIT");
    assert(atto_verify_batch_proof(db,"a","main","op",0,2,&c)==ATTO_EVENT_OK);
    assert(atto_verify_batch_proof(db,"a","main","op",0,2,NULL)==ATTO_EVENT_OK);
    events[0].bytes="two";events[1].bytes="one";assert(atto_verify_batch_proof(db,"a","main","op",0,2,&c)==ATTO_EVENT_OPERATION_CONFLICT);events[0].bytes="one";events[1].bytes="two";
    c.outbox_count=0;assert(atto_verify_batch_proof(db,"a","main","op",0,2,&c)==ATTO_EVENT_OPERATION_CONFLICT);c.outbox_count=1;
    sql(db,"DELETE FROM atto_event_stream_outbox");row(db,"atto_event_stream_outbox","item_index",0,"forged");assert(atto_verify_batch_proof(db,"a","main","op",0,2,NULL)==ATTO_EVENT_CORRUPT);
    sql(db,"DELETE FROM atto_event_stream_outbox");row(db,"atto_event_stream_outbox","item_index",0,"notify");sql(db,"DELETE FROM atto_event_stream_events WHERE version=1");assert(atto_verify_batch_proof(db,"a","main","op",0,2,NULL)==ATTO_EVENT_CORRUPT);
    assert(sqlite3_close(db)==SQLITE_OK);puts("PASS 8 native SQLite batch-proof checks");return 0;
}
